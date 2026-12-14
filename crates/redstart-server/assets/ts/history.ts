/** Session loading, creation, config extraction, and silent snapshot synchronization. */
import { apiGet, apiPost, rpcCall } from '@rs/api';
import { acceptSnapshotResponseRev, beginSnapshotSession, parseCatalogRev } from '@rs/catalog_rev';
import { extractConfigOptions } from '@rs/config_popover';
import { $, CONCISE_MODE_SYSTEM_PROMPT, getBasePrefix, getErrorMessage, isRecord } from '@rs/dom';
import { isAbortError } from '@rs/effect_slots';
import { applyInlineAvailableCommands, attachPendingElicitations } from '@rs/elicitation';
import * as interactive from '@rs/interactive_state';
import { hydratePendingInteractiveFromSnapshot } from '@rs/phase3';
import * as plan from '@rs/plan';
import * as ss from '@rs/session_store';
import * as sessions from '@rs/sessions';
import * as snap from '@rs/snapshot_merge';
import * as st from '@rs/state';
import * as tabStatus from '@rs/tab_status';
import * as tlView from '@rs/timeline';
import * as telemetry from '@rs/turn_telemetry';
import type { ConfigOption, PlanStep, SessionRecord, TimelineItem } from '@rs/types';
import { applyUsageUpdate, renderUsagePill } from '@rs/usage';
import { teardownMediaElements } from '@rs/workspace_media';

const { appHooks, state } = st;

export type DefaultMcpServer = { type: 'http'; name: string; url: string; headers: never[] };
type TurnHint = { label?: string | null; agent_id?: string | null };

interface SessionSnapshotResponse {
  cwd?: string | null;
  loaded_from_agent?: boolean;
  catalog_rev?: number;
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
  Object.assign(state, {
    isReplaying: false,
    replayBuffer: buffer,
    replayPlanSteps: null,
    replayConfigOptions: null,
    ...(keepUsage ? {} : { replayUsage: null }),
  });
}

function prepareTransition(): void {
  if (appHooks.isPttActive()) appHooks.stopPtt({ cancel: true });
  plan.saveCurrentDraft();
  plan.saveSessionCache();
  appHooks.ttsStop();
  ss.sessionEffects.cancel(ss.EFFECT_SLOTS.SILENT_SNAPSHOT);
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
  tlView.setLiveActivity(label);
}

function showNoticeIfNotDisconnect(prefix: string, err: unknown, fallback: string): void {
  const msg = getErrorMessage(err, fallback);
  if (!['Connection switched', 'Disconnected', 'Reconnecting'].includes(msg)) {
    st.showTransientNotice(`${prefix}: ${msg}`, 4500);
  }
}

export function getDefaultMcp(): DefaultMcpServer[] {
  const loc = globalThis.location;
  const url = loc && (loc.hostname === '127.0.0.1' || loc.hostname === 'localhost')
    ? `${loc.origin}${getBasePrefix()}/mcp`
    : 'http://127.0.0.1:9123/mcp';
  return [{ type: 'http', name: 'redstart-server', url, headers: [] }];
}

export { extractConfigOptions };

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

export async function selectSession(
  rawSession: string | SessionRecord | Record<string, unknown>,
  persist = true,
): Promise<void> {
  const s: SessionRecord | null = typeof rawSession === 'string'
    ? { sessionId: rawSession, cwd: state.cwd, title: null }
    : sessions.normalizeSession(rawSession);
  if (!s?.sessionId) return;
  prepareTransition();
  const loadGen = ss.dispatchSessionAction({ type: 'session_transition_started' }).loadGen;
  const ws = state.ws;
  const { sessionId: sid, cwd, title } = s;
  state.sessionId = sid;
  beginSnapshotSession(sid);
  tabStatus.clearSessionBrowserNotification(sid);
  applySessionCwd(cwd);
  if (persist) persistActive(sid);
  sessions.upsertLocalSession(sid, { cwd: cwd || state.cwd, title: title || undefined }, false);
  const cached = state.sessionCache.get(sid) || null;
  const cachedItems = cached ? cached.items.map((it) => ({ ...it })) : [];
  const knownTurn = state.activeTurns.get(sid) || null;
  const cachedCompleted = telemetry.countCompletedAssistantTurns(cachedItems, Boolean(knownTurn));
  telemetry.ensureTurnTelemetryAnchor(sid, cachedCompleted);
  clearReplayState(false, []);
  resetSessionView(false);
  plan.restoreDraft(sid);
  void appHooks.fetchSessionQueue(sid);
  let telemetrySettled = false;
  void telemetry.fetchSessionTelemetry(sid).finally(() => {
    telemetrySettled = true;
  });
  state.isReplaying = true;
  tlView.setLiveActivity(isWsOpen(ws) && knownTurn ? (knownTurn.label || 'Working…') : null);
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
    Object.assign(state, {
      items: cached.items.map((it) => ({ ...it })),
      planSteps: cached.planSteps.map((step) => ({ ...step })),
      usage: cached.usage ? { ...cached.usage } : null,
      isPinnedToBottom: cached.isPinnedToBottom,
    });
    cached.expandedDetails?.forEach((k) => state.expandedDetails.add(k));
    cached.expandedTopLevelDetails?.forEach((k) => state.expandedTopLevelDetails.add(k));
    if (cached.configOptions?.length) {
      state.configOptions = cached.configOptions.slice();
      appHooks.renderConfigOptions();
    }
    renderUsagePill();
    plan.renderPlanBar();
    tlView.renderTimeline(true);
    if (tl) {
      if (!cached.isPinnedToBottom) {
        state.autoScrollingUntil = Math.max(state.autoScrollingUntil, Date.now() + 300);
        tl.scrollTop = cached.scrollTop;
      }
      tlView.resetTimelineScrollTracking(tl);
    }
  } else {
    resetSessionView(true);
    if (tl) {
      teardownMediaElements(tl);
      tl.innerHTML = tlView.renderTimelineLoadingShimmer();
      state.autoScrollingUntil = Math.max(state.autoScrollingUntil, Date.now() + 300);
      tl.scrollTop = tl.scrollHeight;
      tlView.resetTimelineScrollTracking(tl);
    }
    const bar = $('rs-live-progress');
    if (bar) bar.hidden = false;
  }
  const preFetchPending = interactive.snapshotPendingInteractiveIds(sid);
  const { activeTurnsRev: activeRevBefore, wsLiveEventRev: wsRevBefore } = ss
    .getSessionStoreState();
  const openPromise = ss.sessionEffects.runLatest(ss.EFFECT_SLOTS.SESSION_OPEN, async (ctx) => {
    let openErr: unknown = null;
    const snapshot = await apiPost<SessionSnapshotResponse>(
      `/api/sessions/${encodeURIComponent(sid)}/open`,
      { agent_id: state.activeAgentId || null, cwd: state.cwd, mcp_servers: getDefaultMcp() },
      { signal: ctx.signal },
    ).catch((err) => {
      if (!isAbortError(err)) openErr = err;
      return null;
    });
    if (!ctx.isCurrent() || loadGen !== ss.getSessionStoreState().loadGen || state.ws !== ws) {
      return;
    }
    if (snapshot && !acceptSnapshotResponseRev(sid, parseCatalogRev(snapshot.catalog_rev))) return;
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
    const useSnap = snapItems.length > 0 &&
      Boolean(snapshot?.loaded_from_agent || snapItems.length >= cachedItems.length);
    const baseItems = useSnap
      ? snapItems
      : (snapItems.length ? snap.appendLiveDeltaItems(cachedItems, snapItems) : cachedItems);
    const eph = useSnap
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
    state.planSteps = livePlan?.length
      ? livePlan
      : (snapshot
        ? parseSnapshotPlan(snapshot.plan)
        : (cached?.planSteps.map((s) => ({ ...s })) ?? []));
    if (state.replayUsage) {
      state.usage = state.replayUsage;
      state.replayUsage = null;
    } else if (snapshot?.usage) {
      applyUsageUpdate(snapshot.usage);
    }
    renderUsagePill();
    tl?.classList.remove('is-loading');
    const storeAfter = ss.getSessionStoreState();
    const activeTurnsChanged = storeAfter.activeTurnsRev !== activeRevBefore;
    const hadLiveWs = storeAfter.wsLiveEventRev !== wsRevBefore;
    const liveTurn = state.activeTurns.get(sid) || null;
    const activeTurn = activeTurnsChanged
      ? liveTurn
      : (snapshot ? (snapshot.active_turn || null) : liveTurn);
    const wsOpen = isWsOpen(ws);
    if (!wsOpen) {
      tlView.setLiveActivity(null);
      const bar = $('rs-live-progress');
      if (bar) bar.hidden = true;
    } else if (activeTurn) {
      activateTurn(sid, activeTurn);
    } else if (hasPendingInput(sid)) {
      tlView.setLiveActivity('Waiting for input…');
    } else if (state.localPromptSessions.has(sid)) {
      tlView.setLiveActivity(liveTurn?.label || 'Working…');
    } else {
      if (snapshot && !activeTurnsChanged && !hadLiveWs && state.activeTurns.has(sid)) {
        plan.clearSessionActiveTurn(sid);
      }
      tlView.setLiveActivity(null);
      const bar = $('rs-live-progress');
      if (bar && !state.isGenerating) bar.hidden = true;
      if (!snapshot || hadLiveWs || activeTurnsChanged) void plan.syncActiveTurns();
    }
    if (openErr && wsOpen) {
      showNoticeIfNotDisconnect('Could not load session', openErr, 'Could not load session');
    }
    const curTitleEl = $('rs-session-title');
    if (curTitleEl?.textContent === 'Loading…') {
      curTitleEl.textContent = (title || tabStatus.getSessionDisplayTitle(sid)) ||
        (state.items.length || !snapshot ? sid.slice(0, 12) : 'New session');
    }
    plan.renderPlanBar();
    if (
      snapshot && telemetrySettled && telemetry.needsSessionTelemetryRefresh(
        sid,
        cachedCompleted,
        telemetry.countCompletedAssistantTurns(state.items, state.isGenerating),
      )
    ) void telemetry.fetchSessionTelemetry(sid);
    tlView.renderTimeline(!cached);
    if (state.isPinnedToBottom) tlView.syncTimelinePinnedBottom();
    appHooks.syncComposerActionButton();
    plan.saveSessionCache();
    void appHooks.refreshInspector();
    appHooks.refreshAttentionInbox();
  });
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
  const startLoadGen = ss.getSessionStoreState().loadGen;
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
    if (startLoadGen === ss.getSessionStoreState().loadGen && state.ws === ws) {
      showNoticeIfNotDisconnect('New session failed', err, 'Could not start session');
      if (!state.openSessionPromise) {
        const titleEl = $('rs-session-title');
        const wasLoading = Boolean(state.isReplaying || titleEl?.textContent === 'Loading…');
        clearReplayState();
        const bar = $('rs-live-progress');
        if (bar && !state.isGenerating) bar.hidden = true;
        if (wasLoading && !state.sessionId) {
          if (titleEl?.textContent === 'Loading…') titleEl.textContent = 'New session';
          tlView.renderTimeline();
        }
      }
    }
    return null;
  }
  if (startLoadGen !== ss.getSessionStoreState().loadGen || state.ws !== ws) return null;
  state.openSessionPromise = null;
  ss.sessionEffects.cancel(ss.EFFECT_SLOTS.SESSION_OPEN);
  ss.sessionEffects.cancel(ss.EFFECT_SLOTS.SILENT_SNAPSHOT);
  const loadGen = ss.dispatchSessionAction({ type: 'session_transition_started' }).loadGen;
  clearReplayState();
  applySessionCwd(nextCwd);
  tlView.setLiveActivity(null);
  if (Array.isArray(res?.availableCommands)) applyInlineAvailableCommands(res.availableCommands);
  state.sessionId = newId;
  beginSnapshotSession(newId);
  state.replayUsage = null;
  resetSessionView(true);
  plan.updateJumpLatestBtn();
  plan.restoreDraft(newId);
  state.configOptions = extractConfigOptions(res);
  appHooks.renderConfigOptions();
  const titleEl = $('rs-session-title');
  if (titleEl) titleEl.textContent = 'New session';
  tabStatus.syncTabStatus();
  const nowSecs = Math.floor(Date.now() / 1000);
  sessions.upsertLocalSession(newId, {
    cwd: state.cwd,
    title: null,
    liveState: 'live_local',
    updated_at: nowSecs,
  }, true);
  persistActive(newId);
  await sessions.refreshSessions(true);
  if (loadGen !== ss.getSessionStoreState().loadGen || state.ws !== ws) return newId;
  tlView.renderTimeline(true);
  void appHooks.refreshInspector();
  return newId;
}

export function refreshCurrentSessionSnapshotSilently(): Promise<void> {
  if (!state.sessionId || state.isReplaying || !isWsOpen(state.ws)) return Promise.resolve();
  return ss.sessionEffects.runCoalesced(ss.EFFECT_SLOTS.SILENT_SNAPSHOT, async (ctx) => {
    if (!state.sessionId || state.isReplaying || !isWsOpen(state.ws) || !ctx.isCurrent()) return;
    const ws = state.ws;
    const sid = state.sessionId;
    const { loadGen, wsLiveEventRev: wsRev, activeTurnsRev: activeRev } = ss.getSessionStoreState();
    const q = state.activeAgentId ? `?agent=${encodeURIComponent(state.activeAgentId)}` : '';
    try {
      const preFetchPending = interactive.snapshotPendingInteractiveIds(sid);
      const snapshot = await apiGet<SessionSnapshotResponse | null>(
        `/api/sessions/${encodeURIComponent(sid)}/snapshot${q}`,
        { signal: ctx.signal },
      );
      if (
        !ctx.isCurrent() || !snapshot || state.sessionId !== sid ||
        ss.getSessionStoreState().loadGen !== loadGen || state.isReplaying ||
        state.ws !== ws || !isWsOpen(ws) ||
        !acceptSnapshotResponseRev(sid, parseCatalogRev(snapshot.catalog_rev))
      ) return;
      const snapAfter = ss.getSessionStoreState();
      const hadLiveWs = snapAfter.wsLiveEventRev !== wsRev;
      const activeTurnsChanged = snapAfter.activeTurnsRev !== activeRev;
      const hasLocalPrompt = state.localPromptSessions.has(sid);
      const prevCompleted = telemetry.countCompletedAssistantTurns(state.items, state.isGenerating);
      telemetry.ensureTurnTelemetryAnchor(sid, prevCompleted);
      let changed = false;
      if (!hadLiveWs && !hasLocalPrompt) {
        const pruned = hydratePendingInteractiveFromSnapshot(sid, snapshot, preFetchPending);
        const snapItems = parseSnapshotItems(snapshot.items);
        const eph = snap.extractAnchoredEphemerals(state.items);
        const merged = attachPending(
          snap.reinsertAnchoredDividers(
            snap.appendLiveDeltaItems(snapItems, eph.others),
            eph.dividers,
          ),
          sid,
        );
        if (snap.shouldApplySilentSnapshotItems(state.items, merged)) {
          state.items = merged;
          changed = true;
        } else if (state.items.length) {
          const next = attachPending(
            interactive.filterPrunedInteractiveItems(state.items, pruned, sid),
            sid,
          );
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
      }
      if (snapshot.active_turn) {
        if (!activeTurnsChanged && !hadLiveWs && !hasLocalPrompt) {
          activateTurn(sid, snapshot.active_turn);
        }
      } else if (!hasLocalPrompt && !hadLiveWs && !activeTurnsChanged && !hasPendingInput(sid)) {
        if (state.activeTurns.has(sid)) plan.clearSessionActiveTurn(sid);
        tlView.setLiveActivity(null);
      }
      if (
        telemetry.needsSessionTelemetryRefresh(
          sid,
          prevCompleted,
          telemetry.countCompletedAssistantTurns(state.items, state.isGenerating),
        )
      ) void telemetry.fetchSessionTelemetry(sid);
      if (changed) {
        st.scheduleRenderTimeline();
        plan.saveSessionCache();
      }
      appHooks.syncComposerActionButton();
    } catch {
      /* ignore transient silent refresh errors */
    }
  });
}

Object.assign(appHooks, { selectSession, startNewSession, refreshCurrentSessionSnapshotSilently });
