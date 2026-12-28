/** Strongly-typed global Web UI state store and cross-module callback registry. */
import { $, getDefaultCwd, getShellEl, isRecord } from '@rs/dom';
import { applyOpenWorkspaceInspectorClasses } from '@rs/panel_resizers';
import { resetPanelStore } from '@rs/panel_store';
import { resetSessionStore } from '@rs/session_store';
import {
  getTabAgent,
  getTabSessionForAgent,
  setTabAgent,
  setTabSessionForAgent,
} from '@rs/ws_reconnect';
import type {
  AuthRequiredTimelineItem,
  ConfigOption,
  ElicitationTimelineItem,
  PendingFile,
  PendingImage,
  PermissionOption,
  PermissionTimelineItem,
  QueuedPrompt,
  SavedClientState,
  SessionRecord,
  SubagentTimelineItem,
  WebState,
} from '@rs/types';

export interface AppHooks {
  apiPost: (path: string, body: unknown) => Promise<unknown>;
  renderTimeline: (scroll?: boolean) => void;
  syncTimelinePinnedBottom: (force?: boolean) => void;
  renderConfigOptions: () => void;
  renderSessions: () => void;
  renderPlanBar: () => void;
  renderUsagePill: () => void;
  renderPromptQueue: () => void;
  renderSlashPopup: () => void;
  renderPendingAttachments: () => void;
  sessionRecencyScore: (s: SessionRecord) => number;
  setSessionActiveTurn: (sid: string, label: string, agentId: string | null) => void;
  setLiveActivity: (label: string | null) => void;
  clearSessionNeedsInput: (sid: string) => void;
  syncComposerActionButton: () => void;
  syncTabStatus: () => void;
  updateJumpLatestBtn: () => void;
  updateAgentChipActivity: () => void;
  updateTopbarCwd: () => void;
  openFileHistory: (path: string) => void;
  openWorkspaceInspector: (skipPolling?: boolean) => void;
  refreshInspector: (force?: boolean) => Promise<void> | void;
  refreshSessions: (forceUnified?: boolean) => Promise<boolean | void>;
  refreshCurrentSessionSnapshotSilently: () => Promise<void>;
  selectSession: (meta: SessionRecord, silent?: boolean) => Promise<void>;
  startNewSession: (cwd?: string | null) => Promise<string | null>;
  syncActiveTurns: () => Promise<void> | void;
  drainPromptQueue: (sid: string) => Promise<void> | void;
  syncPromptQueueView: (sid: string | null) => void;
  enqueuePrompt: (sid: string, payload: Record<string, unknown>) => Promise<void>;
  getActivePendingElicitation: () => ElicitationTimelineItem | PermissionTimelineItem | null;
  buildElicitationCardNode: (item: ElicitationTimelineItem) => HTMLElement;
  buildSubagentCardNode: (item: SubagentTimelineItem, idx?: number) => HTMLElement;
  buildAuthRequiredCardNode: (item: AuthRequiredTimelineItem) => HTMLElement;
  respondPermission: (
    item: PermissionTimelineItem,
    opt: PermissionOption | null,
    answers?: Record<string, string>,
  ) => boolean;
  closeConfigPopover: () => void;
  exportCurrentSessionMarkdown: () => void;
  openNewSessionDialog: () => void;
  saveCurrentDraft: () => void;
  restoreDraft: (sid: string | null) => void;
  saveSessionCache: () => void;
  isBrowserNotificationsEnabled: () => boolean;
  isHardIncompatibleServer: () => boolean;
  applyPrefsUI: () => void;
  ttsStop: () => void;
  ttsFlush: () => void;
  ttsFeedDelta: (text: string) => void;
  stopPtt: (opts?: { cancel?: boolean }) => void;
  isPttActive: () => boolean;
  syncServerSelfUpdateUi: () => void;
  triggerServerSelfUpdate: () => Promise<void> | void;
  scheduleBackgroundServerUpdateCheck: () => void;
  boot: () => Promise<void> | void;
  connectAgent: (agentId: string | null) => Promise<void>;
  ensureSessionConnectedForSend: () => Promise<boolean>;
  updateMeta: (sid: string, patch: Record<string, unknown>) => Promise<void>;
  openConfigPopover: (configId: string) => void;
  switchInspectorTab: (tab: string) => void;
  dispatchPrompt: (opts: {
    text: string;
    images?: PendingImage[];
    files?: PendingFile[];
    interrupt?: boolean;
  }) => Promise<void> | void;
  isConciseModeEnabled: () => boolean;
  resetReplayState: () => void;
  applyBusySendModeFromServer: (mode: string, opts?: { fromBoot?: boolean }) => void;
  refreshSchedules: () => void;
  handlePhoneBridgeAction: (params: Record<string, unknown>) => boolean;
  ttsSpeakChunk: (text: string) => void;
  refreshHostPanelForTheme: () => void;
  syncHostLivePolling: (skipImmediateRefresh?: boolean) => void;
  syncChangesLivePolling: () => void;
  cancelPendingChangesPoll: () => void;
  loadHtmxPanel: (tab: string, force?: boolean) => void;
  fetchSessionQueue: (sid: string) => Promise<void> | void;
  mergeServerQueueWithLocalPending: (sid: string, serverItems: QueuedPrompt[]) => QueuedPrompt[];
  applyInlineAvailableCommands: (rawCommands: unknown[]) => void;
  renderTimelineLoadingShimmer: () => string;
  getMergedSlashCommands: () => Array<{ name: string; description?: string }>;
  refreshAttentionInbox: (force?: boolean) => void;
  handleAttentionTurnFinished: (sessionId: string | null) => void;
  jumpToAgentSession: (agentId: string | null, session: SessionRecord) => Promise<void>;
  markNudgeUsed: (id: string) => void;
  evaluateNudgesSoon: (delayMs?: number) => void;
  hideActiveNudge: () => void;
  syncActiveNudge: () => void;
}

export const appHooks: AppHooks = {
  apiPost: () => Promise.resolve(null),
  renderTimeline: () => {},
  syncTimelinePinnedBottom: () => {},
  renderConfigOptions: () => {},
  renderSessions: () => {},
  renderPlanBar: () => {},
  renderUsagePill: () => {},
  renderPromptQueue: () => {},
  renderSlashPopup: () => {},
  renderPendingAttachments: () => {},
  sessionRecencyScore: () => 0,
  setSessionActiveTurn: () => {},
  setLiveActivity: () => {},
  clearSessionNeedsInput: () => {},
  syncComposerActionButton: () => {},
  syncTabStatus: () => {},
  updateJumpLatestBtn: () => {},
  updateAgentChipActivity: () => {},
  updateTopbarCwd: () => {},
  openFileHistory: () => {},
  openWorkspaceInspector: () => {
    const shell = getShellEl();
    if (shell) applyOpenWorkspaceInspectorClasses(shell);
  },
  refreshInspector: () => {},
  refreshSessions: () => Promise.resolve(),
  refreshCurrentSessionSnapshotSilently: () => Promise.resolve(),
  selectSession: () => Promise.resolve(),
  startNewSession: () => Promise.resolve(null),
  syncActiveTurns: () => {},
  drainPromptQueue: () => {},
  syncPromptQueueView: () => {},
  enqueuePrompt: () => Promise.resolve(),
  getActivePendingElicitation: () => null,
  buildElicitationCardNode: () => document.createElement('div'),
  buildSubagentCardNode: () => document.createElement('details'),
  buildAuthRequiredCardNode: () => document.createElement('div'),
  respondPermission: () => false,
  closeConfigPopover: () => {},
  exportCurrentSessionMarkdown: () => {},
  openNewSessionDialog: () => {},
  saveCurrentDraft: () => {},
  restoreDraft: () => {},
  saveSessionCache: () => {},
  isBrowserNotificationsEnabled: () => false,
  isHardIncompatibleServer: () => false,
  applyPrefsUI: () => {},
  ttsStop: () => {},
  ttsFlush: () => {},
  ttsFeedDelta: () => {},
  stopPtt: () => {},
  isPttActive: () => false,
  syncServerSelfUpdateUi: () => {},
  triggerServerSelfUpdate: () => Promise.resolve(),
  scheduleBackgroundServerUpdateCheck: () => {},
  boot: () => {},
  connectAgent: () => Promise.resolve(),
  ensureSessionConnectedForSend: () => Promise.resolve(false),
  updateMeta: () => Promise.resolve(),
  openConfigPopover: () => {},
  switchInspectorTab: () => {},
  dispatchPrompt: () => {},
  isConciseModeEnabled: () => false,
  resetReplayState: () => {},
  applyBusySendModeFromServer: () => {},
  refreshSchedules: () => {},
  handlePhoneBridgeAction: () => false,
  ttsSpeakChunk: () => {},
  refreshHostPanelForTheme: () => {},
  syncHostLivePolling: () => {},
  syncChangesLivePolling: () => {},
  cancelPendingChangesPoll: () => {},
  loadHtmxPanel: () => {},
  fetchSessionQueue: () => {},
  mergeServerQueueWithLocalPending: (_sid, items) => items,
  applyInlineAvailableCommands: () => {},
  renderTimelineLoadingShimmer: () => '',
  getMergedSlashCommands: () => [],
  refreshAttentionInbox: () => {},
  handleAttentionTurnFinished: () => {},
  jumpToAgentSession: () => Promise.resolve(),
  markNudgeUsed: () => {},
  evaluateNudgesSoon: () => {},
  hideActiveNudge: () => {},
  syncActiveNudge: () => {},
};

export function createInitialState(): WebState {
  return {
    cwd: getDefaultCwd(),
    agents: [],
    activeAgentId: null,
    sessions: [],
    meta: {},
    searchSnippets: {},
    filter: 'recent',
    searchQuery: '',
    sessionId: null,
    configOptions: [],
    openConfigId: null,
    usage: null,
    replayUsage: null,
    usagePopoverOpen: false,
    agentTier: null,
    items: [],
    replayBuffer: null,
    replayPlanSteps: null,
    replayConfigOptions: null,
    sessionCache: new Map(),
    inspectorScroll: {},
    inspectorPanelSigs: {},
    planSteps: [],
    planExpanded: true,
    planVisibleOverride: null,
    isGenerating: false,
    activityLabel: null,
    pendingImages: [],
    pendingFiles: [],
    promptQueues: new Map(),
    drafts: new Map(),
    expandedDetails: new Set(),
    expandedTopLevelDetails: new Set(),
    isPinnedToBottom: true,
    autoScrollingUntil: 0,
    unseenUpdates: 0,
    inspectorTab: 'changes',
    gitStatus: null,
    wsFiles: [],
    wsFilesCwd: '',
    wsFileQuery: '',
    wsExpandedDirs: new Set(),
    wsNestedChildren: {},
    wsExpandedNestedFiles: new Set(),
    wsCollapsedNestedFiles: new Set(),
    wsCompactFolders: true,
    wsNestedExpandDefault: false,
    wsExcludedCount: 0,
    wsIncludeExcluded: false,
    gitHistory: null,
    historyPath: null,
    historyIncludeCheckpoints: false,
    hostStats: null,
    slashCommands: [],
    dirListing: null,
    recentOrder: new Map(),
    activeTurns: new Map(),
    localPromptSessions: new Map(),
    promptDispatchSeq: 0,
    loadingSessions: new Map(),
    pendingPermissions: new Map(),
    pendingElicitations: new Map(),
    resolvedInteractiveIds: new Set(),
    authCaps: null,
    serverHandshake: null,
    compatBannerDismissedKey: null,
    serverUpdateBusy: false,
    serverUpdateAvailable: false,
    queueFetchSeq: new Map(),
    activeTurnsTimer: null,
    clearedActiveTurnsAt: new Map(),
    lastActiveTurnsSig: '',
    openSessionPromise: null,
    reconnectSendPromise: null,
    ws: null,
    rpcId: Math.floor(Math.random() * 1_000_000_000) + 1,
    pendingRpc: new Map(),
    isReplaying: false,
    renderRaf: null,
    savedState: {
      active_agent_id: null,
      active_session_id: null,
      active_cwd: null,
      last_sessions_by_agent: {},
    },
  };
}

export const state: WebState = createInitialState();

export function resetState(): void {
  if (state.activeTurnsTimer !== null) clearTimeout(state.activeTurnsTimer);
  Object.assign(state, createInitialState());
  resetSessionStore();
  resetPanelStore();
}

export function hasDraftForAgent(
  sessionId: string,
  agentId: string | null,
  allowUnscoped = false,
): boolean {
  const d = state.drafts.get(sessionId);
  if (!d || (!d.text.trim() && !d.images.length && !d.files.length)) return false;
  return d.agentId != null ? d.agentId === agentId : (!agentId || allowUnscoped);
}

export { getTabAgent, getTabSessionForAgent, setTabAgent };

export function sessionRecencyScore(s: SessionRecord): number {
  const localTs = state.recentOrder.get(s.sessionId) || 0;
  if (localTs) return localTs;
  const m = state.meta[s.sessionId];
  const rawTs = s.updatedAt || s.updated_at || s.createdAt || s.created_at ||
    (m?.updated_at ? m.updated_at * 1000 : 0);
  if (typeof rawTs === 'number' && Number.isFinite(rawTs)) {
    return rawTs > 1e12 ? rawTs : rawTs * 1000;
  }
  if (typeof rawTs === 'string' && rawTs) {
    const parsed = Date.parse(rawTs);
    if (!Number.isNaN(parsed)) return parsed;
  }
  return 0;
}

export function pickPreferredSession(agentId: string | null): SessionRecord | null {
  const tabSession = getTabSessionForAgent(agentId);
  const savedLast = agentId && state.savedState.last_sessions_by_agent
    ? state.savedState.last_sessions_by_agent[agentId]
    : state.savedState.active_session_id;
  for (const candidate of [tabSession, savedLast]) {
    if (!candidate) continue;
    const found = state.sessions.find(
      (s) => s.sessionId === candidate && !(state.meta[s.sessionId]?.archived),
    );
    if (found) return found;
  }
  const unarchived = state.sessions
    .filter((s) => !(state.meta[s.sessionId]?.archived))
    .sort((a, b) => appHooks.sessionRecencyScore(b) - appHooks.sessionRecencyScore(a));
  return unarchived[0] ?? null;
}

export function persistClientState(patch: Partial<SavedClientState>): void {
  if (patch.active_agent_id) setTabAgent(patch.active_agent_id);
  if (patch.active_session_id) {
    setTabSessionForAgent(patch.active_agent_id || state.activeAgentId, patch.active_session_id);
  }
  const nextByAgent = {
    ...(state.savedState.last_sessions_by_agent || {}),
    ...(patch.active_agent_id && patch.active_session_id
      ? { [patch.active_agent_id]: patch.active_session_id }
      : {}),
  };
  const agentChangedWithoutSession = Boolean(
    patch.active_agent_id &&
      patch.active_agent_id !== state.savedState.active_agent_id &&
      patch.active_session_id === undefined,
  );
  state.savedState = {
    ...state.savedState,
    ...patch,
    ...(agentChangedWithoutSession
      ? { active_session_id: nextByAgent[patch.active_agent_id!] ?? null }
      : {}),
    last_sessions_by_agent: nextByAgent,
  };
  appHooks.apiPost('/api/state', patch).catch(() => {});
}

export function scheduleRenderTimeline(): void {
  if (state.isReplaying || state.renderRaf !== null) return;
  if (typeof requestAnimationFrame !== 'function') return appHooks.renderTimeline();
  state.renderRaf = requestAnimationFrame(() => {
    state.renderRaf = null;
    if (!state.isReplaying) appHooks.renderTimeline();
  });
}

const KNOWN_AGENT_BRANDS = ['qwen', 'claude', 'codex', 'gemini', 'opencode', 'goose'] as const;
const OMP_BRAND_RE = /(?:^|[-_:\s])omp(?:$|[-_:\s])|oh-my-pi/;

export function canonicalAgentBrand(agentId: string | null | undefined): string {
  const raw = String(agentId || '').trim().toLowerCase();
  const matched = KNOWN_AGENT_BRANDS.find((b) => raw.includes(b));
  if (matched) return matched;
  if (OMP_BRAND_RE.test(raw)) return 'omp';
  return 'agy';
}

export function applyAgentAccentTheme(agentId: string | null | undefined): void {
  if (typeof document === 'undefined') return;
  document.documentElement.setAttribute('data-agent', canonicalAgentBrand(agentId));
}

export function isConfigOptionAvailable(opt: unknown): opt is ConfigOption {
  if (!isRecord(opt)) return false;
  if (!isRecord(opt._meta)) return true;
  return !Object.values(opt._meta).some((v) => isRecord(v) && v.available === false);
}

export function normalizeConfigOption(opt: unknown): ConfigOption | null {
  if (!isConfigOptionAvailable(opt)) return null;
  const id = opt.id || opt.configId;
  if (!id) return null;
  if (
    typeof opt.currentValue === 'boolean' &&
    (!Array.isArray(opt.options) || !opt.options.length)
  ) {
    return {
      ...opt,
      id,
      currentValue: String(opt.currentValue),
      options: [{ value: 'false', name: 'Off' }, { value: 'true', name: 'On' }],
    };
  }
  return opt.id ? opt : { ...opt, id };
}

interface NoticePillElement extends HTMLElement {
  _rsNoticeTimer?: ReturnType<typeof setTimeout>;
}

export function showTransientNotice(msg: string, ms = 3500): void {
  const pill = $<NoticePillElement>('rs-activity-pill');
  if (!pill || !msg) return;
  if (pill._rsNoticeTimer !== undefined) clearTimeout(pill._rsNoticeTimer);
  if (pill.dataset) pill.dataset.rsNotice = '1';
  pill.textContent = msg;
  pill.hidden = false;
  pill._rsNoticeTimer = setTimeout(() => {
    if (pill.dataset) delete pill.dataset.rsNotice;
    if (!state.isGenerating) {
      pill.hidden = true;
      pill.textContent = '';
    }
  }, ms);
}

export function applyCurrentModeUpdate(modeId: unknown): void {
  const clean = String(modeId || '').trim();
  if (!clean) return;
  const list = state.isReplaying && Array.isArray(state.replayConfigOptions)
    ? state.replayConfigOptions
    : state.configOptions;
  let changed = false;
  for (const o of list || []) {
    if (o && (o.id === 'mode' || o.category === 'mode')) {
      o.currentValue = clean;
      changed = true;
    }
  }
  if (changed && !state.isReplaying) appHooks.renderConfigOptions();
}

const isTimestamp = (v: unknown): v is string | number | null =>
  typeof v === 'string' || typeof v === 'number' || v === null;

const LEADING_PUA_RE =
  /^[\uE000-\uF8FF\u{F0000}-\u{FFFFD}\u{100000}-\u{10FFFD}][\uE000-\uF8FF\u{F0000}-\u{FFFFD}\u{100000}-\u{10FFFD}\uFE00-\uFE0F\u200D\s]*/u;

export function sanitizeSessionTitle(raw: string | null | undefined): string | null {
  if (typeof raw !== 'string') return null;
  const trimmed = raw.trim();
  if (!trimmed) return null;
  const stripped = trimmed.replace(LEADING_PUA_RE, '').trim();
  return stripped || trimmed;
}

export function normalizeSession(raw: unknown): SessionRecord | null {
  if (!isRecord(raw)) return null;
  const sessionId = typeof raw.sessionId === 'string' && raw.sessionId
    ? raw.sessionId
    : (typeof raw.id === 'string' && raw.id ? raw.id : '');
  if (!sessionId) return null;
  const rec: SessionRecord = { sessionId };
  if (typeof raw.id === 'string') rec.id = raw.id;
  if (typeof raw.title === 'string') rec.title = sanitizeSessionTitle(raw.title);
  else if (raw.title === null) rec.title = null;
  if (typeof raw.cwd === 'string' || raw.cwd === null) rec.cwd = raw.cwd;
  if (typeof raw.agentId === 'string' || raw.agentId === null) rec.agentId = raw.agentId;
  if (isTimestamp(raw.updatedAt)) rec.updatedAt = raw.updatedAt;
  if (isTimestamp(raw.updated_at)) rec.updated_at = raw.updated_at;
  if (isTimestamp(raw.createdAt)) rec.createdAt = raw.createdAt;
  if (isTimestamp(raw.created_at)) rec.created_at = raw.created_at;
  return rec;
}
