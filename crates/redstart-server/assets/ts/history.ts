/** Session loading, creation, config extraction, and silent snapshot synchronization. */
import { apiGet, apiPost, rpcCall } from '@rs/api';
import { $, CONCISE_MODE_SYSTEM_PROMPT, getBasePrefix, getErrorMessage, isRecord } from '@rs/dom';
import { applyInlineAvailableCommands, attachPendingElicitations } from '@rs/elicitation';
import * as interactive from '@rs/interactive_state';
import { hydratePendingInteractiveFromSnapshot } from '@rs/phase3';
import * as plan from '@rs/plan';
import * as sessions from '@rs/sessions';
import * as snap from '@rs/snapshot_merge';
import * as st from '@rs/state';
import * as tabStatus from '@rs/tab_status';
import { renderTimeline, setLiveActivity } from '@rs/timeline';
import {
  countCompletedAssistantTurns,
  ensureTurnTelemetryAnchor,
  fetchSessionTelemetry,
  needsSessionTelemetryRefresh,
} from '@rs/turn_telemetry';
import type { ConfigOption, PlanStep, SessionRecord, TimelineItem } from '@rs/types';
import { applyUsageUpdate, renderUsagePill } from '@rs/usage';
import { teardownMediaElements } from '@rs/workspace_media';

const { appHooks, state } = st;

export interface DefaultMcpServer {
  type: 'http';
  name: string;
  url: string;
  headers: never[];
}

type TurnHint = { label?: string | null; agent_id?: string | null };

interface SessionSnapshotResponse {
  cwd?: string | null;
  config_options?: unknown[];
  available_commands?: unknown[];
  items?: snap.SnapshotEventRecord[];
  plan?: unknown[];
  usage?: unknown;
  active_turn?: TurnHint | null;
}

const asStr = (v: unknown): string =>
  typeof v === 'string' ? v : (typeof v === 'number' ? String(v) : '');
const isWsOpen = (ws: WebSocket | null): ws is WebSocket =>
  Boolean(ws && ws.readyState === WebSocket.OPEN);
const hasPendingInput = (sid: string): boolean =>
  Boolean(state.pendingPermissions.get(sid)?.length || state.pendingElicitations.get(sid)?.length);
const attachPending = (items: TimelineItem[], sid: string): TimelineItem[] =>
  attachPendingElicitations(attachPendingPermissions(items, sid), sid);
const normalizeConfigList = (raw: unknown): ConfigOption[] =>
  Array.isArray(raw) ? raw.map(st.normalizeConfigOption).filter((o): o is ConfigOption => !!o) : [];
const parseSnapshotItems = (raw: snap.SnapshotEventRecord[] | undefined): TimelineItem[] =>
  Array.isArray(raw)
    ? raw.map(snap.snapshotItemToTimelineItem).filter((i): i is TimelineItem => !!i)
    : [];
const parseSnapshotPlan = (raw: unknown): PlanStep[] =>
  Array.isArray(raw)
    ? raw.flatMap((step) => {
      if (!isRecord(step)) return [];
      const title = asStr(step.content) || asStr(step.title);
      return title ? [{ content: title, title, status: asStr(step.status) || 'pending' }] : [];
    })
    : [];

function clearReplayState(
  callHook = true,
  buffer: TimelineItem[] | null = null,
  keepUsage = false,
): void {
  if (callHook) appHooks.resetReplayState();
  state.isReplaying = false;
  state.replayBuffer = buffer;
  state.replayPlanSteps = null;
  state.replayConfigOptions = null;
  if (!keepUsage) state.replayUsage = null;
}

function prepareTransition(): void {
  if (appHooks.isPttActive()) appHooks.stopPtt({ cancel: true });
  plan.saveCurrentDraft();
  plan.saveSessionCache();
  appHooks.ttsStop();
  state.silentSnapshotPending = false;
}

function applySessionCwd(nextCwd: string | null | undefined): void {
  const prevCwd = state.cwd;
  if (nextCwd) state.cwd = nextCwd;
  if (state.cwd !== prevCwd) state.historyPath = null;
  appHooks.updateTopbarCwd();
}

const persistActive = (sid: string): void =>
  st.persistClientState({
    active_agent_id: state.activeAgentId,
    active_session_id: sid,
    active_cwd: state.cwd,
  });

function resetSessionView(clearTimeline: boolean): void {
  state.planVisibleOverride = null;
  state.expandedDetails.clear();
  state.expandedTopLevelDetails.clear();
  state.unseenUpdates = 0;
  if (!clearTimeline) return;
  state.items = [];
  state.planSteps = [];
  state.usage = null;
  state.isPinnedToBottom = true;
  renderUsagePill();
  plan.renderPlanBar();
}

function activateTurn(sid: string, turn: TurnHint): void {
  const label = turn.label || 'Working…';
  plan.setSessionActiveTurn(sid, label, turn.agent_id || state.activeAgentId);
  setLiveActivity(label);
}

function buildLegacyOption(
  id: 'mode' | 'model',
  name: string,
  container: unknown,
  keys: readonly [string, string, 'id' | 'modelId'],
): ConfigOption | null {
  if (!isRecord(container)) return null;
  const list = container[keys[0]];
  if (!Array.isArray(list) || !list.length) return null;
  const pick = (e: unknown): string => isRecord(e) ? (asStr(e[keys[2]]) || asStr(e.id)) : '';
  const options = list.flatMap((e) =>
    isRecord(e) ? [{ value: pick(e), name: asStr(e.name) || pick(e) }] : []
  );
  return options.length
    ? { id, name, currentValue: asStr(container[keys[1]]) || pick(list[0]), options }
    : null;
}

export function getDefaultMcp(): DefaultMcpServer[] {
  const loc = globalThis.location;
  const url = loc && (loc.hostname === '127.0.0.1' || loc.hostname === 'localhost')
    ? `${loc.origin}${getBasePrefix()}/mcp`
    : 'http://127.0.0.1:9123/mcp';
  return [{ type: 'http', name: 'redstart-server', url, headers: [] }];
}

export function extractConfigOptions(res: unknown): ConfigOption[] {
  if (!isRecord(res)) return [];
  if (Array.isArray(res.configOptions) && res.configOptions.length) {
    return normalizeConfigList(res.configOptions);
  }
  return [
    buildLegacyOption('mode', 'Mode', res.modes, ['availableModes', 'currentModeId', 'id']),
    buildLegacyOption('model', 'Model', res.models, [
      'availableModels',
      'currentModelId',
      'modelId',
    ]),
  ].filter((o): o is ConfigOption => o !== null);
}

export function attachPendingPermissions(
  items: TimelineItem[],
  sessionId: string | null,
): TimelineItem[] {
  for (const p of (sessionId ? state.pendingPermissions.get(sessionId) : undefined) ?? []) {
    if (
      !p.resolved &&
      !items.some((i) => i.type === 'permission' && !i.resolved && i.requestId === p.requestId)
    ) items.push(p);
  }
  return items;
}

export function renderTimelineLoadingShimmer(): string {
  return '<div class="rs-loading-stub rs-shimmer-stack" role="status" aria-label="Loading conversation">' +
    '<div class="rs-shimmer-block is-user"><div class="rs-shimmer-line" style="width:72%"></div><div class="rs-shimmer-line" style="width:46%"></div></div>' +
    '<div class="rs-shimmer-block"><div class="rs-shimmer-pill"></div><div class="rs-shimmer-line" style="width:94%"></div><div class="rs-shimmer-line" style="width:88%"></div><div class="rs-shimmer-line" style="width:62%"></div><div class="rs-shimmer-card"></div></div>' +
    '<div class="rs-shimmer-block is-user" style="max-width:62%"><div class="rs-shimmer-line" style="width:80%"></div></div>' +
    '<div class="rs-shimmer-block"><div class="rs-shimmer-line" style="width:91%"></div><div class="rs-shimmer-line" style="width:78%"></div><div class="rs-shimmer-line" style="width:52%"></div></div></div>';
}

export async function selectSession(
  rawSession: string | SessionRecord | Record<string, unknown>,
  persist = true,
): Promise<void> {
  const s: SessionRecord | null = typeof rawSession === 'string'
    ? { sessionId: rawSession, cwd: state.cwd, title: null }
    : sessions.normalizeSession(rawSession);
  if (!s?.sessionId) return;
  prepareTransition();
  const seq = ++state.loadSeq;
  const ws = state.ws;
  const { sessionId: sid, cwd, title } = s;
  state.sessionId = sid;
  tabStatus.clearSessionBrowserNotification(sid);
  applySessionCwd(cwd);
  if (persist) persistActive(sid);
  sessions.upsertLocalSession(sid, { cwd: cwd || state.cwd, title: title || undefined }, false);
  const cached = state.sessionCache.get(sid) || null;
  const cachedItems = cached ? cached.items.map((it) => ({ ...it })) : [];
  const knownTurn = state.activeTurns.get(sid) || null;
  const cachedCompleted = countCompletedAssistantTurns(cachedItems, Boolean(knownTurn));
  ensureTurnTelemetryAnchor(sid, cachedCompleted);
  clearReplayState(false, []);
  resetSessionView(false);
  plan.restoreDraft(sid);
  void appHooks.fetchSessionQueue(sid);
  let telemetrySettled = false;
  void fetchSessionTelemetry(sid).finally(() => {
    telemetrySettled = true;
  });
  state.isReplaying = true;
  setLiveActivity(knownTurn ? (knownTurn.label || 'Working…') : null);
  const titleEl = $('rs-session-title');
  if (titleEl) {
    titleEl.textContent = (title || tabStatus.getSessionDisplayTitle(sid)) ||
      (cached ? sid.slice(0, 12) : 'Loading…');
  }
  tabStatus.syncTabStatus();
  sessions.renderSessions();
  const tl = $('rs-timeline');
  tl?.classList.remove('is-loading');
  if (cached) {
    state.items = cached.items.map((it) => ({ ...it }));
    state.planSteps = cached.planSteps.map((step) => ({ ...step }));
    state.usage = cached.usage ? { ...cached.usage } : null;
    state.isPinnedToBottom = cached.isPinnedToBottom;
    cached.expandedDetails?.forEach((k) => state.expandedDetails.add(k));
    cached.expandedTopLevelDetails?.forEach((k) => state.expandedTopLevelDetails.add(k));
    if (cached.configOptions?.length) {
      state.configOptions = cached.configOptions.slice();
      appHooks.renderConfigOptions();
    }
    renderUsagePill();
    plan.renderPlanBar();
    renderTimeline(true);
    if (tl && !cached.isPinnedToBottom) tl.scrollTop = cached.scrollTop;
  } else {
    resetSessionView(true);
    if (tl) {
      teardownMediaElements(tl);
      tl.innerHTML = renderTimelineLoadingShimmer();
      tl.scrollTop = tl.scrollHeight;
    }
    const bar = $('rs-live-progress');
    if (bar) bar.hidden = false;
  }
  const preFetchPending = interactive.snapshotPendingInteractiveIds(sid);
  const activeSeqBefore = state.activeTurnsSeq || 0;
  const wsSeqBefore = state.wsLiveEventSeq || 0;
  const openPromise = (async (): Promise<void> => {
    const snapshot = await apiPost<SessionSnapshotResponse>(
      `/api/sessions/${encodeURIComponent(sid)}/open`,
      { agent_id: state.activeAgentId || null, cwd: state.cwd, mcp_servers: getDefaultMcp() },
    ).catch(() => null);
    if (seq !== state.loadSeq || state.ws !== ws) return;
    if (snapshot?.cwd && snapshot.cwd.trim() && snapshot.cwd !== state.cwd) {
      applySessionCwd(snapshot.cwd);
      sessions.upsertLocalSession(sid, { cwd: snapshot.cwd }, false);
    }
    const liveDeltas = state.replayBuffer || [];
    const { replayPlanSteps: livePlan, replayConfigOptions: liveCfg } = state;
    clearReplayState(false, null, true);
    const snapCfg = normalizeConfigList(snapshot?.config_options);
    if (snapCfg.length || liveCfg?.length) {
      state.configOptions = snapCfg.length ? snapCfg : normalizeConfigList(liveCfg);
      appHooks.renderConfigOptions();
    }
    if (Array.isArray(snapshot?.available_commands)) {
      applyInlineAvailableCommands(snapshot.available_commands);
    }
    const snapItems = parseSnapshotItems(snapshot?.items);
    const baseItems = snapItems.length ? snapItems : cachedItems;
    const eph = snapItems.length
      ? snap.extractAnchoredEphemerals(cachedItems)
      : { dividers: [], others: [] };
    const pruned = snapshot
      ? hydratePendingInteractiveFromSnapshot(sid, snapshot, preFetchPending)
      : null;
    const cleanBase = interactive.filterPrunedInteractiveItems(baseItems, pruned, sid);
    const cleanDeltas = interactive.filterResolvedInteractiveItems(liveDeltas, sid);
    const merged = snap.reinsertAnchoredDividers(
      snap.appendLiveDeltaItems(cleanBase, eph.others.concat(cleanDeltas)),
      eph.dividers,
    );
    state.items = attachPending(merged, sid);
    state.planSteps = livePlan?.length ? livePlan : parseSnapshotPlan(snapshot?.plan);
    if (state.replayUsage) {
      state.usage = state.replayUsage;
      state.replayUsage = null;
    } else if (snapshot?.usage) {
      applyUsageUpdate(snapshot.usage);
    }
    renderUsagePill();
    tl?.classList.remove('is-loading');
    const activeTurnsChanged = (state.activeTurnsSeq || 0) !== activeSeqBefore;
    const hadLiveWs = (state.wsLiveEventSeq || 0) !== wsSeqBefore;
    const liveTurn = state.activeTurns.get(sid) || null;
    const activeTurn = activeTurnsChanged
      ? liveTurn
      : (snapshot ? (snapshot.active_turn || null) : liveTurn);
    if (activeTurn) {
      activateTurn(sid, activeTurn);
    } else if (hasPendingInput(sid)) {
      setLiveActivity('Waiting for input…');
    } else if (state.localPromptSessions.has(sid)) {
      setLiveActivity(liveTurn?.label || 'Working…');
    } else {
      if (snapshot && !activeTurnsChanged && !hadLiveWs && state.activeTurns.has(sid)) {
        plan.clearSessionActiveTurn(sid);
      }
      setLiveActivity(null);
      const bar = $('rs-live-progress');
      if (bar && !state.isGenerating) bar.hidden = true;
      if (!snapshot || hadLiveWs || activeTurnsChanged) void plan.syncActiveTurns();
    }
    const curTitleEl = $('rs-session-title');
    if (curTitleEl?.textContent === 'Loading…') {
      curTitleEl.textContent = (title || tabStatus.getSessionDisplayTitle(sid)) ||
        (state.items.length ? sid.slice(0, 12) : 'New session');
    }
    const shouldRefreshTelemetry = Boolean(
      snapshot &&
        telemetrySettled &&
        needsSessionTelemetryRefresh(
          sid,
          cachedCompleted,
          countCompletedAssistantTurns(state.items, state.isGenerating),
        ),
    );
    plan.renderPlanBar();
    if (shouldRefreshTelemetry) void fetchSessionTelemetry(sid);
    renderTimeline(!cached);
    appHooks.syncComposerActionButton();
    plan.saveSessionCache();
    void appHooks.refreshInspector();
    appHooks.refreshAttentionInbox();
  })();
  state.openSessionPromise = openPromise;
  try {
    await openPromise;
  } finally {
    if (state.openSessionPromise === openPromise) state.openSessionPromise = null;
  }
}

export async function startNewSession(targetCwd?: string | null): Promise<string | null> {
  prepareTransition();
  const nextCwd = typeof targetCwd === 'string' && targetCwd.trim() ? targetCwd.trim() : state.cwd;
  const startLoadSeq = state.loadSeq;
  const ws = state.ws;
  const newParams: Record<string, unknown> = { cwd: nextCwd, mcpServers: getDefaultMcp() };
  if (appHooks.isConciseModeEnabled()) {
    newParams._meta = { redstart: { systemPromptAppend: CONCISE_MODE_SYSTEM_PROMPT } };
  }
  let res: { sessionId?: string | null; id?: string | null; availableCommands?: unknown[] } | null;
  let newId = '';
  try {
    res = await rpcCall('session/new', newParams);
    newId = isRecord(res) ? (asStr(res.sessionId) || asStr(res.id)) : '';
    if (!newId) throw new Error('Server did not return a session ID');
  } catch (err) {
    if (startLoadSeq === state.loadSeq && state.ws === ws) {
      const msg = getErrorMessage(err, 'Could not start session');
      if (!['Connection switched', 'Disconnected', 'Reconnecting'].includes(msg)) {
        st.showTransientNotice(`New session failed: ${msg}`, 4500);
      }
      if (!state.openSessionPromise) {
        const titleEl = $('rs-session-title');
        const wasLoading = Boolean(state.isReplaying || titleEl?.textContent === 'Loading…');
        clearReplayState();
        const bar = $('rs-live-progress');
        if (bar && !state.isGenerating) bar.hidden = true;
        if (wasLoading && !state.sessionId) {
          if (titleEl?.textContent === 'Loading…') titleEl.textContent = 'New session';
          renderTimeline();
        }
      }
    }
    return null;
  }
  if (startLoadSeq !== state.loadSeq || state.ws !== ws) return null;
  const seq = ++state.loadSeq;
  clearReplayState();
  applySessionCwd(nextCwd);
  setLiveActivity(null);
  if (Array.isArray(res?.availableCommands)) applyInlineAvailableCommands(res.availableCommands);
  state.sessionId = newId;
  state.replayUsage = null;
  resetSessionView(true);
  plan.updateJumpLatestBtn();
  plan.restoreDraft(newId);
  state.configOptions = extractConfigOptions(res);
  appHooks.renderConfigOptions();
  const titleEl = $('rs-session-title');
  if (titleEl) titleEl.textContent = 'New session';
  tabStatus.syncTabStatus();
  sessions.upsertLocalSession(newId, { cwd: state.cwd, title: null }, true);
  persistActive(newId);
  await sessions.refreshSessions();
  if (seq !== state.loadSeq || state.ws !== ws) return newId;
  renderTimeline(true);
  void appHooks.refreshInspector();
  return newId;
}

export async function refreshCurrentSessionSnapshotSilently(): Promise<void> {
  if (!state.sessionId || state.isReplaying || !isWsOpen(state.ws)) return;
  const ws = state.ws;
  if (state.silentSnapshotInFlight) {
    state.silentSnapshotPending = true;
    return;
  }
  const { sessionId: sid, loadSeq: seq } = state;
  const wsSeq = state.wsLiveEventSeq || 0;
  const activeSeq = state.activeTurnsSeq || 0;
  const q = state.activeAgentId ? `?agent=${encodeURIComponent(state.activeAgentId)}` : '';
  state.silentSnapshotInFlight = true;
  state.silentSnapshotPending = false;
  try {
    const preFetchPending = interactive.snapshotPendingInteractiveIds(sid);
    const snapshot = await apiGet<SessionSnapshotResponse | null>(
      `/api/sessions/${encodeURIComponent(sid)}/snapshot${q}`,
    );
    if (
      !snapshot || state.sessionId !== sid || state.loadSeq !== seq || state.isReplaying ||
      state.ws !== ws || !isWsOpen(ws)
    ) return;
    const prevCompleted = countCompletedAssistantTurns(state.items, state.isGenerating);
    ensureTurnTelemetryAnchor(sid, prevCompleted);
    const pruned = hydratePendingInteractiveFromSnapshot(sid, snapshot, preFetchPending);
    const snapItems = parseSnapshotItems(snapshot.items);
    const eph = snap.extractAnchoredEphemerals(state.items);
    const merged = attachPending(
      snap.reinsertAnchoredDividers(snap.appendLiveDeltaItems(snapItems, eph.others), eph.dividers),
      sid,
    );
    let changed = false;
    if (snap.shouldApplySilentSnapshotItems(state.items, merged)) {
      state.items = merged;
      changed = true;
    } else if (state.items.length) {
      const baseCur = interactive.filterPrunedInteractiveItems(state.items, pruned, sid);
      const next = attachPending(baseCur, sid);
      if (snap.silentSnapshotSignature(next) !== snap.silentSnapshotSignature(state.items)) {
        state.items = next;
        changed = true;
      }
    }
    const nextPlan = parseSnapshotPlan(snapshot.plan);
    if (nextPlan.length) plan.applyPlanSteps(nextPlan);
    if (snapshot.usage) {
      applyUsageUpdate(snapshot.usage);
      renderUsagePill();
    }
    const hadLiveWs = (state.wsLiveEventSeq || 0) !== wsSeq;
    const activeTurnsChanged = (state.activeTurnsSeq || 0) !== activeSeq;
    if (snapshot.active_turn) {
      if (!activeTurnsChanged && !hadLiveWs) activateTurn(sid, snapshot.active_turn);
    } else if (
      !state.localPromptSessions.has(sid) && !hadLiveWs && !activeTurnsChanged &&
      !hasPendingInput(sid)
    ) {
      if (state.activeTurns.has(sid)) plan.clearSessionActiveTurn(sid);
      setLiveActivity(null);
    }
    const nextCompleted = countCompletedAssistantTurns(state.items, state.isGenerating);
    const shouldRefreshTelemetry = needsSessionTelemetryRefresh(sid, prevCompleted, nextCompleted);
    if (shouldRefreshTelemetry) void fetchSessionTelemetry(sid);
    if (changed) {
      st.scheduleRenderTimeline();
      plan.saveSessionCache();
    }
    appHooks.syncComposerActionButton();
  } catch {
    /* ignore transient silent refresh errors */
  } finally {
    state.silentSnapshotInFlight = false;
    if (state.silentSnapshotPending) {
      state.silentSnapshotPending = false;
      if (state.sessionId && !state.isReplaying && isWsOpen(state.ws)) {
        void refreshCurrentSessionSnapshotSilently();
      }
    }
  }
}

appHooks.selectSession = selectSession;
appHooks.startNewSession = startNewSession;
appHooks.refreshCurrentSessionSnapshotSilently = refreshCurrentSessionSnapshotSilently;
appHooks.renderTimelineLoadingShimmer = renderTimelineLoadingShimmer;
