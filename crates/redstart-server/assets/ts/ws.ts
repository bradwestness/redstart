/** WebSocket connection lifecycle, reconnect-on-send, and Web UI bootstrap. */
import { apiGet, rejectPendingRpcs, rpcCall, wsUrlForAgent } from '@rs/api';
import { resetCatalogRevs } from '@rs/catalog_rev';
import { renderConfigOptions } from '@rs/config_popover';
import { $, getErrorMessage, getShellEl } from '@rs/dom';
import { readDeepLinkAgentId, readDeepLinkSessionId } from '@rs/fleet';
import { selectSession, startNewSession } from '@rs/history';
import { renderSlashPopup } from '@rs/mentions';
import { applyAuthCapabilitiesFromInit, renderPrefsAuthSection } from '@rs/phase3';
import * as plan from '@rs/plan';
import { syncServerSelfUpdateUi } from '@rs/server_update';
import {
  dispatchSessionAction,
  EFFECT_SLOTS,
  getSessionStoreState,
  sessionEffects,
} from '@rs/session_store';
import { refreshSessions, renderSessions } from '@rs/sessions';
import * as st from '@rs/state';
import { clearLocalAgentTabStatus, getSessionDisplayTitle, syncTabStatus } from '@rs/tab_status';
import {
  renderTimeline,
  renderTimelineLoadingShimmer,
  resetTimelineScrollTracking,
  setLiveActivity,
} from '@rs/timeline';
import { mountTimelineLoadingShimmer } from '@rs/timeline_scroll';
import type { SessionRecord } from '@rs/types';
import { renderUsagePill, resetAgentQuotaState } from '@rs/usage';
import { refreshUnifiedSessions, syncTopbarHostAgent } from '@rs/unified_menu';
import * as hs from '@rs/ws_handshake';
import { handleWsMessage } from '@rs/ws_messages';
import * as wr from '@rs/ws_reconnect';

void syncServerSelfUpdateUi;

const { appHooks, state } = st;
const resetConnectionTransientState = (rpcReason: string): void => {
  rejectPendingRpcs(rpcReason);
  state.loadingSessions.clear();
  state.openSessionPromise = null;
  hs.resetReplayState();
  state.resolvedInteractiveIds.clear();
  resetCatalogRevs();
  sessionEffects.cancelAll();
  wr.closeWsQuietly(state.ws);
};
const openAgentSocket = (agentId: string | null): WebSocket => {
  const ws = new WebSocket(wsUrlForAgent(agentId));
  state.ws = ws;
  ws.onmessage = (ev: MessageEvent) => {
    if (state.ws === ws) handleWsMessage(ev.data);
  };
  return ws;
};
let pendingConnectTarget: { agent: string | null; session: SessionRecord | null } | null = null;

const showDisconnectBanner = (): void =>
  wr.showDisconnectBannerIfUnconnected(
    hs.isHardIncompatibleServer() || state.serverUpdateBusy,
    state.ws?.readyState === WebSocket.OPEN,
  );

async function initializeWsHandshake(
  ws: WebSocket,
  updateTitleOnHardIncompat: boolean,
): Promise<boolean> {
  const init = await rpcCall('initialize', hs.buildWebInitializeParams());
  if (state.ws !== ws) return false;
  if (hs.applyServerHandshakeFromInit(init).hardIncompatible) {
    wr.cancelWsAutoReconnect(true);
    wr.setConnStatus('Reload required', false);
    if (updateTitleOnHardIncompat) {
      wr.replaceLoadingTitle('Update required');
      renderTimeline();
    }
    wr.closeWsQuietly(ws);
    return false;
  }
  wr.cancelWsAutoReconnect(true);
  wr.setWsHidden('rs-continue-banner', true);
  applyAuthCapabilitiesFromInit(init);
  if (state.sessionId) hs.notifyViewingSession(state.sessionId);
  wr.setConnStatus(wr.formatAgentInfoLabel(init), true);
  appHooks.scheduleBackgroundServerUpdateCheck();
  return true;
}

const clearActiveTurnsOnDisconnect = (): void => {
  if (state.activeTurnsTimer !== null) {
    clearTimeout(state.activeTurnsTimer);
    state.activeTurnsTimer = null;
  }
  state.activeTurns.clear();
  dispatchSessionAction({ type: 'active_turns_disconnected' });
};
const syncResolvedSessionTitle = (ws: WebSocket, expectedSid: string): void => {
  if (state.ws !== ws || state.sessionId !== expectedSid) return;
  const resolvedTitle = getSessionDisplayTitle(expectedSid);
  if (!resolvedTitle) return;
  wr.setWsText('rs-session-title', resolvedTitle);
  syncTabStatus();
};

export function handleWsClosed(ws: WebSocket): void {
  if (state.ws !== ws) return;
  state.loadingSessions.clear();
  hs.resetReplayState();
  sessionEffects.cancel(EFFECT_SLOTS.ACTIVE_TURNS);
  sessionEffects.cancel(EFFECT_SLOTS.SILENT_SNAPSHOT);
  clearActiveTurnsOnDisconnect();
  plan.updateAgentChipActivity();
  rejectPendingRpcs('Disconnected');
  setLiveActivity(null);
  if (hs.isHardIncompatibleServer()) {
    wr.cancelWsAutoReconnect(true);
    wr.setConnStatus('Reload required', false);
    return wr.setWsHidden('rs-continue-banner', true);
  }
  if (state.serverUpdateBusy) {
    wr.cancelWsAutoReconnect(true);
    wr.setConnStatus('Restarting server…', false);
    return wr.setWsHidden('rs-continue-banner', true);
  }
  wr.setConnStatus('Reconnecting…', false);
  wr.scheduleWsAutoReconnect(
    () => void reconnectInPlace({ persistOnOpen: false, showFailureNotice: false }),
    () => showDisconnectBanner(),
  );
}

export function connectAgent(
  agentId: string | null,
  targetSession: SessionRecord | null = null,
): Promise<void> {
  if (appHooks.isPttActive()) appHooks.stopPtt({ cancel: true });
  wr.cancelWsAutoReconnect(true);
  wr.setWsHidden('rs-continue-banner', true);
  plan.saveCurrentDraft();
  plan.saveSessionCache();
  appHooks.ttsStop();
  const connectLoadGen = dispatchSessionAction({ type: 'agent_connect_started' }).loadGen;
  state.reconnectSendPromise = null;
  state.reconnectSendTarget = null;
  resetConnectionTransientState('Connection switched');
  state.activeAgentId = agentId;
  st.setTabAgent(agentId);
  pendingConnectTarget = { agent: agentId, session: targetSession };
  st.applyAgentAccentTheme(agentId);
  Object.assign(state, {
    sessionId: null,
    sessions: [],
    items: [],
    planSteps: [],
    planVisibleOverride: null,
    isPinnedToBottom: true,
    unseenUpdates: 0,
    configOptions: [],
    authCaps: null,
    slashCommands: [],
    usage: null,
    agentTier: null,
    usagePopoverOpen: false,
  });
  state.expandedDetails.clear();
  state.expandedTopLevelDetails.clear();
  state.pendingPermissions.clear();
  state.pendingElicitations.clear();
  clearLocalAgentTabStatus();
  plan.renderPlanBar();
  plan.updateJumpLatestBtn();
  plan.restoreDraft(null);
  renderPrefsAuthSection();
  renderSlashPopup();
  resetAgentQuotaState();
  setLiveActivity(null);
  renderConfigOptions();
  renderUsagePill();
  renderSessions();
  const { tabSid, expectedSid } = wr.resolveExpectedSessionId(
    agentId,
    targetSession,
    readDeepLinkAgentId(),
    readDeepLinkSessionId(),
    state.savedState,
    state.meta,
  );
  const expectedCached = expectedSid ? state.sessionCache.get(expectedSid) ?? null : null;
  const tlEl = $('rs-timeline');
  if (expectedCached && tlEl) {
    state.items = expectedCached.items.map((it) => ({ ...it }));
    state.isPinnedToBottom = expectedCached.isPinnedToBottom;
    expectedCached.expandedDetails?.forEach((k) => state.expandedDetails.add(k));
    expectedCached.expandedTopLevelDetails?.forEach((k) => state.expandedTopLevelDetails.add(k));
    resetTimelineScrollTracking(tlEl);
    renderTimeline(true, {
      suppressReveal: true,
      restoreScroll: expectedCached.isPinnedToBottom
        ? null
        : { scrollTop: expectedCached.scrollTop, anchor: expectedCached.scrollAnchor ?? null },
    });
  } else if (tlEl) {
    mountTimelineLoadingShimmer(tlEl, renderTimelineLoadingShimmer());
  }
  getShellEl()?.classList.remove('show-mobile-sidebar');
  wr.setWsText(
    'rs-session-title',
    (expectedSid ? getSessionDisplayTitle(expectedSid) : '') || 'Loading…',
  );
  syncTabStatus();
  syncTopbarHostAgent();
  wr.setConnStatus('Connecting…', false);
  const ws = openAgentSocket(agentId);
  ws.onclose = () => handleWsClosed(ws);
  ws.onopen = async () => {
    if (state.ws !== ws) return;
    wr.setWsHidden('rs-continue-banner', true);
    try {
      if (!await initializeWsHandshake(ws, true)) return;
      if (state.ws !== ws) return;
      const urlAgent = readDeepLinkAgentId();
      const deepLinkSid = (!urlAgent || urlAgent === agentId) ? readDeepLinkSessionId() : '';
      const immediateTarget = targetSession ??
        (deepLinkSid ? { sessionId: deepLinkSid } : null);
      if (getSessionStoreState().loadGen === connectLoadGen && immediateTarget) {
        pendingConnectTarget = null;
        wr.stripDeepLinkUrlParams();
        await Promise.all([
          plan.syncActiveTurns(),
          refreshSessions(),
          selectSession(immediateTarget, true),
        ]);
        syncResolvedSessionTitle(ws, immediateTarget.sessionId);
        void refreshUnifiedSessions({ force: true });
      } else {
        const [, catalogOk] = await Promise.all([plan.syncActiveTurns(), refreshSessions()]);
        void refreshUnifiedSessions({ force: true });
        if (state.ws !== ws) return;
        if (getSessionStoreState().loadGen === connectLoadGen) {
          pendingConnectTarget = null;
          wr.stripDeepLinkUrlParams();
          const preferred = st.pickPreferredSession(agentId) ??
            (tabSid && !state.meta[tabSid]?.archived && state.sessions.length === 0
              ? { sessionId: tabSid, cwd: state.cwd }
              : null);
          if (preferred) await selectSession(preferred, true);
          else if (!catalogOk) {
            st.showTransientNotice('Could not load sessions — please retry.', 4500);
            wr.replaceLoadingTitle('Sessions unavailable');
            renderTimeline();
          } else if (
            !await startNewSession() && state.ws === ws &&
            getSessionStoreState().loadGen === connectLoadGen && !state.sessionId
          ) {
            wr.replaceLoadingTitle('New session');
            renderTimeline();
          }
        }
      }
      if (state.ws !== ws) return;
      appHooks.refreshAttentionInbox(true);
    } catch (e) {
      if (state.ws !== ws) return;
      wr.closeWsQuietly(ws);
      if (getSessionStoreState().loadGen === connectLoadGen) renderTimeline();
      wr.setConnStatus(`Error: ${getErrorMessage(e)}`, false);
    }
  };
  return Promise.resolve();
}

const persistActiveSession = (): void =>
  st.persistClientState({
    active_agent_id: state.activeAgentId,
    active_session_id: state.sessionId,
    active_cwd: state.cwd,
  });

export function reconnectInPlace(
  opts: { persistOnOpen?: boolean; showFailureNotice?: boolean } = {},
): Promise<boolean> {
  const { persistOnOpen = false, showFailureNotice = false } = opts;
  if (hs.isHardIncompatibleServer()) return Promise.resolve(false);
  const targetAgent = state.activeAgentId;
  const pendingSession = pendingConnectTarget?.agent === targetAgent
    ? pendingConnectTarget.session
    : null;
  const targetSessionId = state.sessionId || pendingSession?.sessionId || null;
  const targetCwd = state.cwd || pendingSession?.cwd || null;
  if (
    state.reconnectSendPromise && state.reconnectSendTarget?.agent === targetAgent &&
    state.reconnectSendTarget.sessionId === targetSessionId
  ) {
    return persistOnOpen
      ? state.reconnectSendPromise.then((ok) => {
        if (ok && state.sessionId) persistActiveSession();
        return ok;
      })
      : state.reconnectSendPromise;
  }
  if (
    !state.reconnectSendPromise && state.ws?.readyState === WebSocket.OPEN &&
    state.sessionId && !state.isReplaying
  ) {
    wr.cancelWsAutoReconnect(true);
    wr.setWsHidden('rs-continue-banner', true);
    if (persistOnOpen) persistActiveSession();
    return Promise.resolve(true);
  }
  const promise = new Promise<boolean>((resolve) => {
    let settled = false;
    const finish = (ok: boolean): void => {
      if (settled) return;
      settled = true;
      if (state.reconnectSendPromise === promise) {
        state.reconnectSendPromise = null;
        state.reconnectSendTarget = null;
      }
      resolve(ok);
    };
    clearActiveTurnsOnDisconnect();
    resetConnectionTransientState('Reconnecting');
    wr.setConnStatus('Reconnecting…', false);
    const ws = openAgentSocket(targetAgent);
    ws.onclose = () => {
      finish(false);
      handleWsClosed(ws);
    };
    ws.onerror = () => finish(false);
    ws.onopen = async () => {
      if (state.ws !== ws) return finish(false);
      try {
        if (!await initializeWsHandshake(ws, false)) {
          if (state.ws === ws) wr.closeWsQuietly(ws);
          return finish(false);
        }
        const [, catalogOk] = await Promise.all([plan.syncActiveTurns(), refreshSessions(true)]);
        void refreshUnifiedSessions({ force: true });
        if (state.ws !== ws) return finish(false);
        if (targetSessionId) {
          const stillTargetsSame = state.sessionId === targetSessionId ||
            (!state.sessionId && pendingSession?.sessionId === targetSessionId);
          if (!stillTargetsSame) return finish(false);
          const match = state.sessions.find((s) => s.sessionId === targetSessionId) ??
            (pendingSession?.sessionId === targetSessionId ? pendingSession : null) ??
            { sessionId: targetSessionId, cwd: targetCwd };
          pendingConnectTarget = null;
          wr.stripDeepLinkUrlParams();
          await selectSession(match, persistOnOpen);
          syncResolvedSessionTitle(ws, targetSessionId);
        } else {
          if (state.sessionId) return finish(false);
          if (!catalogOk) {
            if (showFailureNotice) {
              st.showTransientNotice('Could not load sessions — please retry.', 4500);
            }
            return finish(false);
          }
          const preferred = st.pickPreferredSession(targetAgent);
          if (preferred) await selectSession(preferred, persistOnOpen);
          else await startNewSession(targetCwd);
        }
        if (state.ws === ws) appHooks.refreshAttentionInbox(true);
        finish(
          Boolean(state.sessionId && (!targetSessionId || state.sessionId === targetSessionId)),
        );
      } catch (err) {
        if (state.ws === ws) {
          wr.closeWsQuietly(ws);
          const msg = getErrorMessage(err, 'Reconnect failed');
          wr.setConnStatus(showFailureNotice ? `Error: ${msg}` : 'Reconnecting…', false);
          if (
            showFailureNotice &&
            !['Connection switched', 'Disconnected', 'Reconnecting'].includes(msg)
          ) {
            st.showTransientNotice(`Reconnect failed: ${msg}`, 4500);
          }
        }
        finish(false);
      }
    };
  });
  state.reconnectSendPromise = promise;
  state.reconnectSendTarget = { agent: targetAgent, sessionId: targetSessionId };
  return promise;
}

export async function ensureSessionConnectedForSend(): Promise<boolean> {
  if (hs.isHardIncompatibleServer()) return false;
  wr.markVisibleDisconnectBannerReconnecting();
  const pendingSid = state.sessionId;
  while (
    state.ws?.readyState === WebSocket.OPEN && state.isReplaying && state.openSessionPromise
  ) {
    const curOpen = state.openSessionPromise;
    try {
      await curOpen;
    } catch { /* ignore */ }
    if (state.sessionId !== pendingSid) return false;
    if (state.openSessionPromise === curOpen) break;
  }
  return reconnectInPlace({ persistOnOpen: true, showFailureNotice: true });
}

export function triggerReconnectNow(): void {
  if (hs.isHardIncompatibleServer() || state.serverUpdateBusy) return;
  if (state.ws?.readyState === WebSocket.OPEN && !state.reconnectSendPromise) {
    wr.cancelWsAutoReconnect(true);
    wr.setWsHidden('rs-continue-banner', true);
    return;
  }
  if (!state.activeAgentId && !state.sessionId && !state.agents.length) {
    wr.cancelWsAutoReconnect(true);
    wr.setWsHidden('rs-continue-banner', true);
    void boot();
    return;
  }
  wr.setConnStatus('Reconnecting…', false);
  wr.markVisibleDisconnectBannerReconnecting();
  wr.triggerImmediateWsReconnect(
    () => void reconnectInPlace({ persistOnOpen: false, showFailureNotice: false }),
    () => showDisconnectBanner(),
  );
}

export async function boot(): Promise<void> {
  try {
    const [rawCat, rawSaved] = await Promise.all([
      apiGet('/agents'),
      apiGet('/api/state').catch(() => null),
    ]);
    const saved = hs.parseSavedState(rawSaved);
    if (saved) {
      state.savedState = saved;
      if (saved.active_cwd) state.cwd = saved.active_cwd;
      if (saved.busy_send_mode) {
        appHooks.applyBusySendModeFromServer(saved.busy_send_mode, { fromBoot: true });
      }
    }
    appHooks.updateTopbarCwd();
    const { agents, defaultAgent } = hs.parseAgentCatalog(rawCat);
    state.agents = agents;
    const { initialAgent, initialTarget } = wr.resolveInitialBootTarget(
      state.agents,
      defaultAgent,
      saved,
      readDeepLinkAgentId(),
      readDeepLinkSessionId(),
    );
    syncTopbarHostAgent();
    wr.renderBootAgentChips(state.agents, initialAgent, (agentId) => {
      if (hs.isHardIncompatibleServer()) return false;
      wr.stripDeepLinkUrlParams();
      st.persistClientState({ active_agent_id: agentId });
      void connectAgent(agentId);
      return true;
    });
    plan.updateAgentChipActivity();
    void connectAgent(initialAgent, initialTarget);
  } catch {
    void connectAgent(null);
  }
  void appHooks.refreshInspector();
}

export async function jumpToAgentSession(
  agentId: string | null,
  target: SessionRecord,
): Promise<void> {
  if (hs.isHardIncompatibleServer()) return;
  const cleanAgent = (agentId || '').trim() || null;
  if (!cleanAgent || cleanAgent === state.activeAgentId) {
    const existing = state.sessions.find((s) => s.sessionId === target.sessionId) ?? target;
    await selectSession(existing);
    return;
  }
  const wrap = $('rs-agent-chips');
  wrap?.querySelectorAll<HTMLElement>('.rs-chip').forEach((chip) =>
    chip.classList.toggle('active', chip.dataset.agentId === cleanAgent)
  );
  wr.stripDeepLinkUrlParams();
  st.persistClientState({
    active_agent_id: cleanAgent,
    active_session_id: target.sessionId,
    ...(target.cwd ? { active_cwd: target.cwd } : {}),
  });
  await connectAgent(cleanAgent, target);
}

Object.assign(appHooks, { boot, connectAgent, jumpToAgentSession, ensureSessionConnectedForSend });
